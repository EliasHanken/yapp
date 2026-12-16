//! Webhook signatures (ADR-0016 section 5): lowercase hex HMAC-SHA256, keyed with the
//! secret's UTF-8 bytes, over `v1:` + the Unix timestamp + `:` + the raw body.

use hmac::{KeyInit, Mac};

/// `v1=<hex>` for `body` sent at `timestamp` under `secret`.
pub fn signature(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
    mac.update(format!("v1:{timestamp}:").as_bytes());
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("v1={hex}")
}

/// The `YAPP-Signature` header: one signature per secret, newest first (two only while a
/// rotation overlaps).
pub fn header(secrets: &[&str], timestamp: i64, body: &[u8]) -> String {
    secrets
        .iter()
        .map(|s| signature(s, timestamp, body))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &[u8] = br#"{"a":1}"#;
    // Computed independently: Python's hmac over the same bytes.
    const NEW: &str = "v1=ef1334a9d5639a181b46acb9cb4b25eb33218ed552c8cee85938b01106d33558";
    const OLD: &str = "v1=649a42398743f972641bb970bfb2050325e203f55279c6b59d3659efba7eed09";

    #[test]
    fn the_signature_matches_an_independent_hmac() {
        assert_eq!(signature("yapp_whsec_test", 1_765_880_130, BODY), NEW);
        assert_ne!(signature("yapp_whsec_test", 1_765_880_131, BODY), NEW);
        assert_ne!(
            signature("yapp_whsec_test", 1_765_880_130, b"{\"a\":2}"),
            NEW
        );
    }

    #[test]
    fn during_a_rotation_both_secrets_sign_newest_first() {
        assert_eq!(header(&["yapp_whsec_test"], 1_765_880_130, BODY), NEW);
        assert_eq!(
            header(&["yapp_whsec_test", "yapp_whsec_old"], 1_765_880_130, BODY),
            format!("{NEW},{OLD}")
        );
    }
}
