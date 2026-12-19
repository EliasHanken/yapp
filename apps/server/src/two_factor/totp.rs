//! TOTP (RFC 6238): HMAC-SHA1 over the 30-second step, 6 digits, which every
//! authenticator app reads. Codes are compared in constant time; a step is accepted from
//! the one before to the one after (clocks drift), and never twice.

use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha1::Sha1;
use subtle::ConstantTimeEq as _;

/// Seconds per step.
pub const PERIOD: u64 = 30;
/// Digits in a code.
pub const DIGITS: usize = 6;
/// Bytes in a secret: 160 bits, as RFC 4226 recommends.
pub const SECRET_BYTES: usize = 20;
/// Who the authenticator app says the code is for.
pub const ISSUER: &str = "YAPP";

/// A new secret from the OS's random numbers.
pub fn new_secret() -> anyhow::Result<[u8; SECRET_BYTES]> {
    let mut secret = [0u8; SECRET_BYTES];
    getrandom::fill(&mut secret).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
    Ok(secret)
}

/// The step `unix` seconds fall in.
pub fn step_at(unix: u64) -> u64 {
    unix / PERIOD
}

/// The code for `step` (RFC 4226's HOTP with the step as counter), zero-padded.
pub fn code_for_step(secret: &[u8], step: u64) -> String {
    format!("{:0width$}", hotp(secret, step), width = DIGITS)
}

/// RFC 4226 section 5.3: dynamic truncation of HMAC-SHA1, as a `DIGITS`-digit number.
fn hotp(secret: &[u8], counter: u64) -> u32 {
    // HMAC takes a key of any length.
    #[allow(clippy::expect_used)]
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC takes any key length");
    mac.update(&counter.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = usize::from(hash[hash.len() - 1] & 0x0f);
    let word = u32::from_be_bytes([
        hash[offset] & 0x7f,
        hash[offset + 1],
        hash[offset + 2],
        hash[offset + 3],
    ]);
    word % 10u32.pow(DIGITS as u32)
}

/// The code at `unix` seconds.
pub fn code_at(secret: &[u8], unix: u64) -> String {
    code_for_step(secret, step_at(unix))
}

/// The step `code` belongs to, among the one before `now`, `now` and the one after, if
/// it's later than `last` (the last step accepted). Spaces in `code` are ignored; anything
/// but six digits matches nothing.
pub fn accepted_step(secret: &[u8], code: &str, now: u64, last: Option<u64>) -> Option<u64> {
    let code: String = code.chars().filter(|c| *c != ' ').collect();
    if code.len() != DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Every step in the window is compared, each in constant time, so how long this
    // takes says nothing about which digits were right.
    let mut found = None;
    for step in [now.saturating_sub(1), now, now.saturating_add(1)] {
        let same = code_for_step(secret, step)
            .as_bytes()
            .ct_eq(code.as_bytes());
        if bool::from(same) && last.is_none_or(|last| step > last) {
            found = Some(step);
        }
    }
    found
}

/// The secret as people type it: base32 without padding.
pub fn encode_secret(secret: &[u8]) -> String {
    BASE32_NOPAD.encode(secret)
}

/// [`encode_secret`] undone; spaces and case don't matter.
pub fn decode_secret(text: &str) -> Option<Vec<u8>> {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    BASE32_NOPAD.decode(clean.as_bytes()).ok()
}

/// What the QR code holds: `otpauth://totp/YAPP:<username>?secret=…&issuer=YAPP&…`.
pub fn uri(username: &str, secret: &[u8]) -> String {
    format!(
        "otpauth://totp/{ISSUER}:{}?secret={}&issuer={ISSUER}&algorithm=SHA1&digits={DIGITS}&period={PERIOD}",
        percent_encode(username),
        encode_secret(secret),
    )
}

/// Every byte outside RFC 3986's unreserved characters as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 appendix B's SHA-1 key.
    const RFC_SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn codes_match_the_rfc_6238_sha1_vectors() {
        // Appendix B gives 8 digits; a 6-digit code is the last six.
        for (unix, eight) in [
            (59, "94287082"),
            (1_111_111_109, "07081804"),
            (1_111_111_111, "14050471"),
            (1_234_567_890, "89005924"),
            (2_000_000_000, "69279037"),
            (20_000_000_000, "65353130"),
        ] {
            assert_eq!(code_at(RFC_SECRET, unix), eight[2..], "at {unix}");
        }
    }

    #[test]
    fn a_code_counts_from_the_step_before_to_the_step_after() {
        let now = step_at(1_234_567_890);
        let at = |step| code_for_step(RFC_SECRET, step);
        assert_eq!(accepted_step(RFC_SECRET, &at(now), now, None), Some(now));
        assert_eq!(
            accepted_step(RFC_SECRET, &at(now - 1), now, None),
            Some(now - 1)
        );
        assert_eq!(
            accepted_step(RFC_SECRET, &at(now + 1), now, None),
            Some(now + 1)
        );
        assert_eq!(accepted_step(RFC_SECRET, &at(now - 2), now, None), None);
        assert_eq!(accepted_step(RFC_SECRET, &at(now + 2), now, None), None);
    }

    #[test]
    fn a_step_at_or_before_the_last_one_used_never_counts_again() {
        let now = step_at(1_234_567_890);
        let at = |step| code_for_step(RFC_SECRET, step);
        assert_eq!(accepted_step(RFC_SECRET, &at(now), now, Some(now)), None);
        assert_eq!(
            accepted_step(RFC_SECRET, &at(now - 1), now, Some(now - 1)),
            None
        );
        assert_eq!(
            accepted_step(RFC_SECRET, &at(now), now, Some(now - 1)),
            Some(now)
        );
        // Used ahead of time: the step after, then now's, which is older.
        assert_eq!(
            accepted_step(RFC_SECRET, &at(now), now, Some(now + 1)),
            None
        );
    }

    #[test]
    fn only_six_digits_are_a_code() {
        let now = step_at(59);
        let code = code_for_step(RFC_SECRET, now);
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        assert_eq!(accepted_step(RFC_SECRET, &spaced, now, None), Some(now));
        for wrong in ["", "28708", "2870822", "abcdef", "２８７０８２", "-28708"] {
            assert_eq!(accepted_step(RFC_SECRET, wrong, now, None), None, "{wrong}");
        }
    }

    #[test]
    fn the_secret_is_base32_without_padding_and_reads_back() {
        let secret = new_secret().unwrap();
        let text = encode_secret(&secret);
        assert_eq!(text.len(), 32);
        assert!(!text.contains('='));
        assert_eq!(decode_secret(&text.to_lowercase()).unwrap(), secret);
        assert_ne!(new_secret().unwrap(), secret, "random");
    }

    #[test]
    fn the_uri_names_yapp_and_the_account_and_says_how_codes_are_made() {
        let secret = [0u8; SECRET_BYTES];
        assert_eq!(
            uri("dana", &secret),
            "otpauth://totp/YAPP:dana?secret=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\
             &issuer=YAPP&algorithm=SHA1&digits=6&period=30"
        );
        // Anything outside RFC 3986's unreserved characters is percent-encoded.
        assert!(uri("a b:c/é", &secret).starts_with("otpauth://totp/YAPP:a%20b%3Ac%2F%C3%A9?"));
    }
}
