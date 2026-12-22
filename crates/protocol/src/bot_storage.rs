//! What a bot keeps between its runs: small JSON values by key, one installation's its
//! own (`GET`, `PUT` and `DELETE /v1/bot/storage/{key}`, ADR-0016 section 9). They are
//! deleted when the app is uninstalled.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Keys one installation may keep.
pub const MAX_STORAGE_KEYS: usize = 500;
/// The largest value: its JSON, without the whitespace.
pub const MAX_STORAGE_VALUE_BYTES: usize = 16 * 1024;
/// All of an installation's keys and values together.
pub const MAX_STORAGE_BYTES: usize = 1024 * 1024;
/// The longest key.
pub const MAX_STORAGE_KEY_CHARS: usize = 100;

/// Whether `key` can name a value: 1 to 100 ASCII letters, digits, `.`, `_`, `:` and `-`,
/// starting with a letter or a digit (so never `..`, which addresses would drop).
pub fn is_storage_key(key: &str) -> bool {
    key.len() <= MAX_STORAGE_KEY_CHARS
        && key.starts_with(|c: char| c.is_ascii_alphanumeric())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// `PUT /v1/bot/storage/{key}`: what to keep there, any JSON value, replacing what was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutStorageRequest {
    pub value: serde_json::Value,
}

/// `GET /v1/bot/storage/{key}`: what's kept there. A key with nothing is `404`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredValueDto {
    pub value: serde_json::Value,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_plain_and_short() {
        let longest = "k".repeat(MAX_STORAGE_KEY_CHARS);
        for ok in ["games", "game:0193b7a2-5c1e", "a.b_c-D9", "7", &longest] {
            assert!(is_storage_key(ok), "{ok}");
        }
        let too_long = "k".repeat(MAX_STORAGE_KEY_CHARS + 1);
        for bad in ["", "..", ".", "-a", "a b", "a/b", "é", "a\0", &too_long] {
            assert!(!is_storage_key(bad), "{bad:?}");
        }
    }
}
