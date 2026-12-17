//! Checking that a webhook came from the YAPP server (ADR-0016 section 5).
//!
//! Every webhook carries `YAPP-Timestamp` (Unix seconds, when the attempt was signed) and
//! `YAPP-Signature`: `v1=<hex>`, or `v1=<hex>,v1=<hex>` while the app's secret is being
//! rotated. A signature is lowercase hex HMAC-SHA256, keyed with the secret's UTF-8
//! bytes, over `v1:` + the timestamp + `:` + the raw body. A request is genuine when
//! **any** `v1` value matches **any** secret held (the new one and, for a day after a
//! rotation, the old one), compared in constant time; and its timestamp is within five
//! minutes of our clock, either way, so a captured request can't be replayed later.
//! Replays inside the window are caught by delivery id ([`crate::dedup`]).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{KeyInit, Mac};
use yapp_protocol::events::EventEnvelope;

use crate::secret::WebhookSecret;

/// The header naming the attempt's signing time.
pub const TIMESTAMP_HEADER: &str = "YAPP-Timestamp";
/// The header carrying the signatures.
pub const SIGNATURE_HEADER: &str = "YAPP-Signature";
/// How far a webhook's timestamp may be from our clock, either way.
pub const REPLAY_WINDOW: Duration = Duration::from_secs(300);
/// The most signatures looked at in one header: two during a rotation, and room for a
/// future scheme beside them. More is not a genuine request.
const MAX_SIGNATURES: usize = 4;

type HmacSha256 = hmac::Hmac<sha2::Sha256>;

/// Why a webhook was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("missing the {0} header")]
    MissingHeader(&'static str),
    #[error("YAPP-Timestamp isn't a Unix time")]
    BadTimestamp,
    #[error("the timestamp is {0} s from our clock, more than the replay window allows")]
    Stale(u64),
    #[error("no signature matches")]
    BadSignature,
    #[error("the body isn't an event: {0}")]
    BadBody(String),
}

impl VerifyError {
    /// The HTTP status to answer with: `400` for a body we can't read, `401` otherwise.
    /// Either way the server retries, so a genuine event isn't lost to a bad clock.
    pub fn status(&self) -> u16 {
        match self {
            VerifyError::BadBody(_) => 400,
            _ => 401,
        }
    }
}

/// A webhook as received: its two headers and its raw body, before any parsing.
#[derive(Debug, Clone, Copy)]
pub struct WebhookRequest<'a> {
    pub timestamp: Option<&'a str>,
    pub signature: Option<&'a str>,
    pub body: &'a [u8],
}

impl<'a> WebhookRequest<'a> {
    /// The request from a header lookup (`header("YAPP-Signature")`), whatever HTTP
    /// library the bot uses. Header names are passed as the ADR writes them; look them
    /// up case-insensitively.
    pub fn from_headers(header: impl Fn(&str) -> Option<&'a str>, body: &'a [u8]) -> Self {
        WebhookRequest {
            timestamp: header(TIMESTAMP_HEADER),
            signature: header(SIGNATURE_HEADER),
            body,
        }
    }
}

/// Checks webhooks against the app's secret, and the previous one during a rotation.
#[derive(Debug, Clone)]
pub struct WebhookVerifier {
    secrets: Vec<WebhookSecret>,
    window: Duration,
}

impl WebhookVerifier {
    /// A verifier for `secret`.
    pub fn new(secret: WebhookSecret) -> WebhookVerifier {
        WebhookVerifier {
            secrets: vec![secret],
            window: REPLAY_WINDOW,
        }
    }

    /// Also accept `previous`, the secret before a rotation, while the server still
    /// signs with both (24 hours, or until the developer ends the overlap). There are
    /// never more than two: a second call replaces the first.
    pub fn with_previous(mut self, previous: WebhookSecret) -> WebhookVerifier {
        self.secrets.truncate(1);
        self.secrets.push(previous);
        self
    }

    /// Check `req` against our clock, and read its event.
    pub fn verify(&self, req: &WebhookRequest<'_>) -> Result<EventEnvelope, VerifyError> {
        self.verify_at(req, unix_now())
    }

    /// [`Self::verify`], with `now` as our clock (Unix seconds).
    pub fn verify_at(
        &self,
        req: &WebhookRequest<'_>,
        now: i64,
    ) -> Result<EventEnvelope, VerifyError> {
        let timestamp = req
            .timestamp
            .ok_or(VerifyError::MissingHeader(TIMESTAMP_HEADER))?;
        let signature = req
            .signature
            .ok_or(VerifyError::MissingHeader(SIGNATURE_HEADER))?;
        let timestamp: i64 = timestamp
            .trim()
            .parse()
            .map_err(|_| VerifyError::BadTimestamp)?;
        let skew = now.abs_diff(timestamp);
        if skew > self.window.as_secs() {
            return Err(VerifyError::Stale(skew));
        }
        if !signature_matches(&self.secrets, timestamp, req.body, signature) {
            return Err(VerifyError::BadSignature);
        }
        serde_json::from_slice(req.body).map_err(|e| VerifyError::BadBody(e.to_string()))
    }
}

/// Whether any `v1` signature in `header` is `body`'s at `timestamp` under any of
/// `secrets`. Each comparison is constant-time ([`Mac::verify_slice`]); values that
/// aren't `v1=` and 64 hex digits are skipped.
pub fn signature_matches(
    secrets: &[WebhookSecret],
    timestamp: i64,
    body: &[u8],
    header: &str,
) -> bool {
    let mut matched = false;
    for value in header.split(',').take(MAX_SIGNATURES) {
        let Some(tag) = value.trim().strip_prefix("v1=").and_then(decode_hex) else {
            continue;
        };
        for secret in secrets {
            // No early return: every pair is checked, so timing says nothing about which.
            matched |= mac(secret, timestamp, body).verify_slice(&tag).is_ok();
        }
    }
    matched
}

/// `v1=<hex>` for `body` signed at `timestamp` with `secret`: what the server sends. For
/// tests, and for bots that want to sign requests to themselves.
pub fn sign(secret: &WebhookSecret, timestamp: i64, body: &[u8]) -> String {
    let digest = mac(secret, timestamp, body).finalize().into_bytes();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("v1={hex}")
}

fn mac(secret: &WebhookSecret, timestamp: i64, body: &[u8]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(secret.expose().as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC takes a key of any length"));
    mac.update(format!("v1:{timestamp}:").as_bytes());
    mac.update(body);
    mac
}

/// 32 bytes from 64 hex digits (either case), or `None`.
fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() != 64 {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16);
    hex.as_bytes()
        .chunks(2)
        .map(|pair| Some((digit(pair[0])? * 16 + digit(pair[1])?) as u8))
        .collect()
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
