//! Reading a value whose `type` names its kind, when a newer server may send kinds this
//! build doesn't know: those are kept as they came, so that a cache holds them for the
//! app's next version, which may know them.

use serde::de::{Deserialize, Deserializer, Error as _};
use serde_json::Value;

/// Read a value of one of `kinds` with `known`, strictly; of any other kind, as it came.
pub(crate) fn read<'de, D: Deserializer<'de>, T>(
    from: D,
    kinds: &[&str],
    known: fn(Value) -> Result<T, serde_json::Error>,
    unknown: fn(Value) -> T,
) -> Result<T, D::Error> {
    let value = Value::deserialize(from)?;
    let kind = value.get("type").and_then(Value::as_str);
    if kind.is_some_and(|kind| !kinds.contains(&kind)) {
        return Ok(unknown(value));
    }
    known(value).map_err(D::Error::custom)
}
