//! The server's side of the compatibility rule (ADR-0007): a client reads a value it
//! doesn't know as `Unknown`, but a request is strict. A field marked
//! `#[serde(deserialize_with = "crate::strict::known")]` refuses a value its enum
//! doesn't know, so the server never sees `Unknown`, and the request fails to decode
//! (`invalid_request`) as it did before the catch-all existed.

use serde::{Deserialize, Deserializer, de::Error};
use yapp_domain::Known;

/// Decode a `T`, refusing its `Unknown` catch-all.
pub fn known<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Known,
{
    let value = T::deserialize(d)?;
    if value.is_known() {
        Ok(value)
    } else {
        Err(D::Error::custom("a value this server doesn't know"))
    }
}

/// Decode a list of `T`, refusing any `Unknown` in it.
pub fn known_all<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Known,
{
    let values = Vec::<T>::deserialize(d)?;
    if values.iter().all(Known::is_known) {
        Ok(values)
    } else {
        Err(D::Error::custom("a value this server doesn't know"))
    }
}

/// [`known_all`] for a list that may be left out (`#[serde(default)]` says so when it is).
pub fn some_known_all<'de, D, T>(d: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Known,
{
    known_all(d).map(Some)
}

/// [`known`] for a value that may be left out, as [`some_known_all`].
pub fn some_known<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Known,
{
    known(d).map(Some)
}
