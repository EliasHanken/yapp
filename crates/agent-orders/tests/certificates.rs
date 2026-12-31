//! Which day keys the agent's computer trusts.

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use support::*;
use yapp_agent_orders::*;

/// Where the parts of a certificate begin.
const KIND_COUNT: usize = 20 + 32 + 32 + 8 + 8;

/// Reads the example `certificate` after `change`, truly signed by the device's key.
fn read_changed(change: impl FnOnce(&mut Vec<u8>)) -> Result<SignedDayCert, Malformed> {
    let mut signed = without_signature(&example("certificate")).to_vec();
    change(&mut signed);
    let signature = chip_signs(&signed);
    SignedDayCert::from_bytes(&[signed.as_slice(), signature.as_bytes()].concat())
}

fn desk_with(certificate: SignedDayCert) -> Desk {
    Desk {
        certificate,
        ..Desk::default()
    }
}

#[test]
fn a_change_anywhere_in_the_bytes_is_refused() {
    let whole = example("certificate");
    for at in 0..whole.len() {
        let mut changed = whole.clone();
        changed[at] ^= 1;
        if let Ok(certificate) = SignedDayCert::from_bytes(&changed) {
            let refusal = desk_with(certificate).refuses(&draft());
            assert!(
                matches!(
                    refusal,
                    Refusal::CertificateSignature | Refusal::UnknownDevice
                ),
                "byte {at}: {refusal:?}"
            );
        }
    }
}

#[test]
fn cut_and_lengthened_certificates_are_refused() {
    let whole = example("certificate");
    for length in 0..whole.len() {
        assert!(SignedDayCert::from_bytes(&whole[..length]).is_err());
    }
    assert_eq!(
        read_changed(|signed| signed.push(1)).unwrap_err(),
        Malformed::LeftOver
    );
}

#[test]
fn the_higher_s_of_the_same_signature_is_refused() {
    let other = SignedDayCert::from_bytes(&example("certificate_with_the_higher_s")).unwrap();
    assert_eq!(
        desk_with(other).refuses(&draft()),
        Refusal::CertificateSignature
    );
}

#[test]
fn a_device_that_isnt_trusted_lets_no_key_in() {
    let mut key = *device().as_x963();
    key[64] ^= 1;
    let other = DevicePublicKey::from_x963(&key).unwrap();
    let desk = |devices| Desk {
        devices,
        ..Desk::default()
    };
    assert_eq!(desk(vec![]).refuses(&draft()), Refusal::UnknownDevice);
    assert_eq!(desk(vec![other]).refuses(&draft()), Refusal::UnknownDevice);
    assert_eq!(desk(vec![other, device()]).takes(&draft()).text(), TEXT);
}

#[test]
fn a_certificate_that_somebody_else_made_for_their_own_key_is_refused() {
    let their_chip = SigningKey::from_slice(&[5; 32]).unwrap();
    let their_day_key = DayKey::from_random(&[6; 32]).unwrap();
    let order = draft().sign(&their_day_key).unwrap();
    let refusal = |device: DeviceKeyFingerprint| {
        let to_sign = DayCertDraft {
            day_key: their_day_key.public(),
            device,
            ..certificate_draft()
        }
        .to_sign()
        .unwrap();
        let signature: Signature = their_chip.sign(to_sign.bytes());
        let signature = DeviceSignature::from_raw(signature.to_bytes().as_slice()).unwrap();
        let whole = [to_sign.bytes(), signature.as_bytes()].concat();
        desk_with(SignedDayCert::from_bytes(&whole).unwrap())
            .take(&order, &mut Disk::default())
            .unwrap_err()
    };
    let their_public = their_chip.verifying_key().to_sec1_point(false);
    let theirs = DevicePublicKey::from_x963(their_public.as_bytes()).unwrap();
    assert_eq!(refusal(theirs.fingerprint()), Refusal::UnknownDevice);
    // It says it's by the owner's device.
    assert_eq!(
        refusal(device().fingerprint()),
        Refusal::CertificateSignature
    );
}

#[test]
fn a_key_that_the_certificate_doesnt_name_is_refused() {
    let other = DayKey::from_random(&[7; 32]).unwrap();
    let order = draft().sign(&other).unwrap();
    let refused = Desk::default().take(&order, &mut Disk::default());
    assert_eq!(refused.unwrap_err(), Refusal::AnotherDayKey);

    // It names the right key, and is signed by another.
    let signed = example("order");
    let forged = signed_anyway(without_signature(&signed), "agent_secret");
    let order = SignedOrder::from_bytes(&forged).unwrap();
    let refused = Desk::default().take(&order, &mut Disk::default());
    assert_eq!(refused.unwrap_err(), Refusal::Signature);
}

#[test]
fn a_kind_that_the_certificate_leaves_out_is_refused() {
    let certificate = certify(&DayCertDraft {
        kinds: DayKinds::new(&[Kind::Steer, Kind::YesSmall]).unwrap(),
        ..certificate_draft()
    });
    assert_eq!(
        desk_with(certificate).refuses(&draft()),
        Refusal::KindNotAllowed(Kind::Order)
    );
}

#[test]
fn a_certificate_cant_allow_what_needs_the_devices_own_key() {
    for kind in [Kind::YesBig, Kind::Policy, Kind::DeviceAdd] {
        assert_eq!(
            DayKinds::new(&[Kind::Order, kind]).unwrap_err(),
            Malformed::NotForADayKey(kind)
        );
        let last = KIND_COUNT + 4;
        assert_eq!(
            read_changed(|signed| signed[last] = kind as u8).unwrap_err(),
            Malformed::NotForADayKey(kind)
        );
    }
}

#[test]
fn the_kinds_are_written_in_one_way_only() {
    assert_eq!(DayKinds::new(&[]).unwrap_err(), Malformed::NoKinds);
    assert_eq!(
        DayKinds::new(&[Kind::Steer, Kind::Order, Kind::Steer]).unwrap(),
        DayKinds::new(&[Kind::Order, Kind::Steer]).unwrap()
    );
    let kinds = |kinds: &[u8]| {
        read_changed(|signed| {
            signed.truncate(KIND_COUNT);
            signed.push(kinds.len() as u8);
            signed.extend_from_slice(kinds);
        })
        .err()
    };
    assert_eq!(kinds(&[1, 2]), None);
    assert_eq!(kinds(&[]), Some(Malformed::NoKinds));
    assert_eq!(kinds(&[2, 1]), Some(Malformed::KindsOutOfOrder));
    assert_eq!(kinds(&[1, 1]), Some(Malformed::KindsOutOfOrder));
    assert_eq!(kinds(&[1, 9]), Some(Malformed::UnknownKind));
}

#[test]
fn a_certificate_lasts_twelve_hours_at_most() {
    let lasting = |seconds: u64| DayCertDraft {
        expires: time(CERTIFICATE_ISSUED + seconds),
        ..certificate_draft()
    };
    assert!(lasting(43_200).to_sign().is_ok());
    assert_eq!(
        lasting(43_201).to_sign().unwrap_err(),
        Malformed::GoodForTooLong
    );
    assert_eq!(
        lasting(0).to_sign().unwrap_err(),
        Malformed::EndsBeforeItBegins
    );
    // Signed by the chip all the same, for a day or without an end.
    let ends = |at: u64| {
        read_changed(|signed| {
            signed[KIND_COUNT - 8..KIND_COUNT].copy_from_slice(&at.to_be_bytes());
        })
        .unwrap_err()
    };
    assert_eq!(ends(CERTIFICATE_ISSUED + 86_400), Malformed::GoodForTooLong);
    assert_eq!(ends(u64::MAX), Malformed::GoodForTooLong);
    assert_eq!(ends(CERTIFICATE_ISSUED - 1), Malformed::EndsBeforeItBegins);
}

#[test]
fn a_certificate_counts_from_its_beginning_to_its_end() {
    let refusal = |now: u64, order_issued: u64| {
        let desk = Desk {
            now,
            ..Desk::default()
        };
        let order = OrderDraft {
            issued: time(order_issued),
            expires: time(order_issued + 600),
            ..draft()
        };
        let order = order.sign(&day_key()).unwrap();
        desk.take(&order, &mut Disk::default()).err()
    };
    let (begins, ends) = (CERTIFICATE_ISSUED, CERTIFICATE_ISSUED + 43_200);
    // The agent's clock may be ten minutes behind.
    assert_eq!(refusal(begins - 600, begins), None);
    assert_eq!(
        refusal(begins - 601, begins),
        Some(Refusal::CertificateNotYet)
    );
    assert_eq!(refusal(ends - 1, ends - 1), None);
    assert_eq!(refusal(ends, ends - 1), Some(Refusal::CertificateOver));
    // The order's own time has to be inside as well.
    assert_eq!(
        refusal(begins, begins - 1),
        Some(Refusal::OutsideCertificate)
    );
    assert_eq!(refusal(ends - 1, ends), Some(Refusal::OutsideCertificate));
}

#[test]
fn a_signature_by_another_chip_shows_on_the_owners_device() {
    let to_sign = certificate_draft().to_sign().unwrap();
    let over_something_else = chip_signs(b"something else");
    assert_eq!(
        to_sign.signed(&over_something_else, &device()).unwrap_err(),
        Refusal::CertificateSignature
    );
}

#[test]
fn a_secret_of_zeros_is_refused() {
    assert_eq!(DayKey::from_random(&[0; 32]).err(), Some(EmptySecret));
    assert_eq!(AgentKey::from_random(&[0; 32]).err(), Some(EmptySecret));
}

#[test]
fn only_a_p256_key_and_signature_are_read() {
    let key = example("device_public");
    assert_eq!(DevicePublicKey::from_x963(&key[1..]), Err(BadKey));
    let mut compressed = key.clone();
    compressed[0] = 2;
    assert_eq!(DevicePublicKey::from_x963(&compressed), Err(BadKey));

    assert_eq!(DeviceSignature::from_raw(&[0; 64]), Err(BadSignature));
    assert_eq!(DeviceSignature::from_raw(&[0xff; 64]), Err(BadSignature));
    assert_eq!(DeviceSignature::from_raw(&[1; 63]), Err(BadSignature));
    let der = example("certificate_signature_der");
    assert_eq!(
        DeviceSignature::from_der(&[der.as_slice(), &[0]].concat()),
        Err(BadSignature)
    );
}
