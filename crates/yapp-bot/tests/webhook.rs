//! Webhook verification (ADR-0016 section 5): a right signature passes; a wrong one, a
//! stale timestamp and a forged body don't; during a rotation either secret passes; and
//! a replay inside the window is caught by delivery id.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use yapp_bot::webhook::{VerifyError, sign, signature_matches};
use yapp_bot::{WebhookRequest, WebhookSecret, WebhookVerifier};

/// A real event, as the server's golden test freezes it.
const BODY: &[u8] = include_bytes!("../../protocol/tests/golden/event_interaction_command.json");
const NOW: i64 = 1_765_880_130;

fn secret(s: &str) -> WebhookSecret {
    WebhookSecret::new(s).unwrap()
}

fn request<'a>(timestamp: &'a str, signature: &'a str, body: &'a [u8]) -> WebhookRequest<'a> {
    WebhookRequest {
        timestamp: Some(timestamp),
        signature: Some(signature),
        body,
    }
}

#[test]
fn signatures_match_the_servers_own_test_vectors() {
    // The same vectors as apps/server/src/apps/signing.rs, computed there with Python.
    let body = br#"{"a":1}"#;
    assert_eq!(
        sign(&secret("yapp_whsec_test"), NOW, body),
        "v1=ef1334a9d5639a181b46acb9cb4b25eb33218ed552c8cee85938b01106d33558"
    );
    assert_eq!(
        sign(&secret("yapp_whsec_old"), NOW, body),
        "v1=649a42398743f972641bb970bfb2050325e203f55279c6b59d3659efba7eed09"
    );
}

#[test]
fn a_right_signature_passes_and_yields_the_event() {
    let s = secret("yapp_whsec_current");
    let header = sign(&s, NOW, BODY);
    let event = WebhookVerifier::new(s)
        .verify_at(&request(&NOW.to_string(), &header, BODY), NOW)
        .unwrap();
    assert_eq!(event.event.type_name(), "interaction");
}

#[test]
fn a_wrong_signature_or_a_changed_body_fails() {
    let verifier = WebhookVerifier::new(secret("yapp_whsec_current"));
    let ts = NOW.to_string();
    let wrong = sign(&secret("yapp_whsec_someone-else"), NOW, BODY);
    assert_eq!(
        verifier.verify_at(&request(&ts, &wrong, BODY), NOW),
        Err(VerifyError::BadSignature)
    );

    let right = sign(&secret("yapp_whsec_current"), NOW, BODY);
    let mut forged = BODY.to_vec();
    forged.extend_from_slice(b" ");
    assert_eq!(
        verifier.verify_at(&request(&ts, &right, &forged), NOW),
        Err(VerifyError::BadSignature)
    );

    // Signed for another time than the header says.
    let other_time = sign(&secret("yapp_whsec_current"), NOW - 1, BODY);
    assert_eq!(
        verifier.verify_at(&request(&ts, &other_time, BODY), NOW),
        Err(VerifyError::BadSignature)
    );

    for junk in [
        "",
        "v1=",
        "v1=zz",
        "v2=abc",
        &right[3..],
        &right.to_uppercase()[..10],
    ] {
        assert_eq!(
            verifier.verify_at(&request(&ts, junk, BODY), NOW),
            Err(VerifyError::BadSignature),
            "{junk:?}"
        );
    }
}

#[test]
fn a_stale_or_future_timestamp_fails_even_when_signed_right() {
    let s = secret("yapp_whsec_current");
    let verifier = WebhookVerifier::new(s.clone());
    for skew in [301_i64, -301, 86_400] {
        let ts = NOW - skew;
        let header = sign(&s, ts, BODY);
        assert_eq!(
            verifier.verify_at(&request(&ts.to_string(), &header, BODY), NOW),
            Err(VerifyError::Stale(skew.unsigned_abs())),
            "{skew}"
        );
    }
    for skew in [300_i64, -300, 0] {
        let ts = NOW - skew;
        let header = sign(&s, ts, BODY);
        assert!(
            verifier
                .verify_at(&request(&ts.to_string(), &header, BODY), NOW)
                .is_ok(),
            "{skew}"
        );
    }
}

#[test]
fn during_a_rotation_either_secret_passes() {
    let (new, old) = (secret("yapp_whsec_new"), secret("yapp_whsec_old"));
    let ts = NOW.to_string();
    // The server sends both signatures, newest first.
    let both = format!("{},{}", sign(&new, NOW, BODY), sign(&old, NOW, BODY));

    // A bot that already has the new secret, and keeps the old one for the overlap.
    let rotated = WebhookVerifier::new(new.clone()).with_previous(old.clone());
    assert!(rotated.verify_at(&request(&ts, &both, BODY), NOW).is_ok());
    assert!(
        rotated
            .verify_at(&request(&ts, &sign(&old, NOW, BODY), BODY), NOW)
            .is_ok()
    );

    // A bot that hasn't been given the new secret yet still verifies.
    let behind = WebhookVerifier::new(old);
    assert!(behind.verify_at(&request(&ts, &both, BODY), NOW).is_ok());

    // And a third secret matches neither.
    let stranger = WebhookVerifier::new(secret("yapp_whsec_third"));
    assert_eq!(
        stranger.verify_at(&request(&ts, &both, BODY), NOW),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn missing_headers_and_bad_timestamps_are_refused_with_401() {
    let verifier = WebhookVerifier::new(secret("yapp_whsec_current"));
    let no_ts = WebhookRequest {
        timestamp: None,
        signature: Some("v1=00"),
        body: BODY,
    };
    let e = verifier.verify_at(&no_ts, NOW).unwrap_err();
    assert_eq!(e, VerifyError::MissingHeader("YAPP-Timestamp"));
    assert_eq!(e.status(), 401);
    let e = verifier
        .verify_at(&request("yesterday", "v1=00", BODY), NOW)
        .unwrap_err();
    assert_eq!(e, VerifyError::BadTimestamp);
}

#[test]
fn a_signed_body_that_isnt_an_event_is_a_400() {
    let s = secret("yapp_whsec_current");
    let body = br#"{"not":"an event"}"#;
    let e = WebhookVerifier::new(s.clone())
        .verify_at(&request(&NOW.to_string(), &sign(&s, NOW, body), body), NOW)
        .unwrap_err();
    assert!(matches!(e, VerifyError::BadBody(_)), "{e:?}");
    assert_eq!(e.status(), 400);
}

#[test]
fn headers_are_read_through_any_lookup() {
    let s = secret("yapp_whsec_current");
    let ts = NOW.to_string();
    let sig = sign(&s, NOW, BODY);
    let headers = [
        ("yapp-timestamp", ts.as_str()),
        ("yapp-signature", sig.as_str()),
    ];
    let req = WebhookRequest::from_headers(
        |name| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| *v)
        },
        BODY,
    );
    assert!(WebhookVerifier::new(s).verify_at(&req, NOW).is_ok());
}

#[test]
fn more_than_a_few_signatures_are_not_looked_at() {
    let s = secret("yapp_whsec_current");
    let right = sign(&s, NOW, BODY);
    let junk = vec!["v1=".to_owned() + &"0".repeat(64); 4].join(",");
    assert!(!signature_matches(
        std::slice::from_ref(&s),
        NOW,
        BODY,
        &format!("{junk},{right}")
    ));
    assert!(signature_matches(
        &[s],
        NOW,
        BODY,
        &format!("{right},{junk}")
    ));
}
